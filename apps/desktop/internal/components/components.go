// Package components is the adapter layer over CrychicUI and MyGo native motion widgets.
// Views depend on this package rather than calling CrychicUI directly, keeping UI tokens,
// labels and third-party widget wiring in one swappable seam.
package components

import (
	"github.com/ELY-Open-Source/CrychicUI/agent"
	"github.com/ELY-Open-Source/CrychicUI/button"
	"github.com/ELY-Open-Source/CrychicUI/sound"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"wb/desktop/internal/model"
	"wb/desktop/internal/store"
	"wb/desktop/internal/theme"
)

func init() {
	// Workbench is a quiet engineering console: never play synthesized UI sounds.
	sound.SetEnabled(false)
}

// Sliding match-transition configs: each tab group passes one unique `mark` pointer so
// MyGo's Match geometry transition glides ONE underline / thumb from tab to tab.
func slideMatchTransition(mark any) s.Attr {
	return ui.Animate(&ui.Transition{Animation: ui.Snappy, Match: mark})
}

// TaskTabs renders the four task sub-tabs with a spring-gliding underline.
// active signal holds tab IDs directly (no bridge signal, no mount side effects).
func TaskTabs(st *store.Store) {
	ids := []string{"session", "changes", "verify", "context"}
	labels := []string{"对话与插话", "代码变更", "验证与截图", "计划与上下文"}
	norm := func(v string) string {
		switch v {
		case "diff":
			return "changes"
		case "", "plan":
			return "session"
		}
		return v
	}
	mark := new(int)
	ui.Row().Style(s.Gap(2), s.Background(theme.Bg)).Children(func() {
		for i, id := range ids {
			tid := id
			lbl := labels[i]
			ui.Button("").Label(lbl).OnClick(func() { st.SetDetailTab(tid) }).Style(
				s.Background(s.RGBA(0, 0, 0, 0)), s.BorderWidth(0), s.Radius(0),
				s.PaddingX(12), s.PaddingY(0), s.AlignSelf(s.Start), s.Align(s.Start),
				s.Hover(s.Background(theme.HoverBg)), theme.TransColor,
			).Children(func() {
				ui.Column().Style(s.Gap(8), s.Align(s.Center), s.PaddingY(9)).Children(func() {
					fg := func() s.Color {
						if norm(st.DetailTab.Get()) == tid {
							return theme.Text
						}
						return theme.TextSub
					}
					ui.Row().Style(s.Gap(6), s.Align(s.Center)).Children(func() {
						ui.Text(lbl).Style(s.TextColor(fg), s.FontSize(12.5), s.FontWeight(500), s.NoWrap(true), theme.TransColor)
					})
					ui.Column().Style(s.Width(s.Fill), s.Height(2), s.Align(s.Start)).Children(func() {
						ui.Show(func() bool { return norm(st.DetailTab.Get()) == tid }, func() {
							ui.Box().Style(s.Position(s.Absolute), s.Insets(0), s.Radius(1), s.Background(theme.Accent), slideMatchTransition(mark))
						})
					})
				})
			})
		}
	})
}

// SlidingPills renders segmented pills whose thumb glides with spring physics via Match.
// sig holds ids directly.
func SlidingPills(label string, sig *ui.Signal[string], ids, labels []string) ui.Element {
	mark := new(int)
	norm := func(v string) string {
		for _, id := range ids {
			if v == id {
				return id
			}
		}
		return ids[0]
	}
	root := ui.Row().Style(s.Background(theme.CardAlt), s.Radius(7), s.Padding(2), s.Gap(2)).Label(label)
	root.Children(func() {
		for i, id := range ids {
			iid := id
			lbl := labels[i]
			activeFn := func() bool { return norm(sig.Get()) == iid }
			ui.Button("").Label(lbl).OnClick(func() { sig.Set(iid) }).Style(
				s.Background(s.RGBA(0, 0, 0, 0)), s.BorderWidth(0), s.Radius(5),
				s.PaddingX(11), s.PaddingY(4), s.AlignSelf(s.Start), s.Align(s.Center), s.Justify(s.Center),
			).Children(func() {
				ui.Show(activeFn, func() {
					ui.Box().Style(
						s.Position(s.Absolute), s.Insets(0), s.Radius(5),
						s.Background(s.Hex("#26354D")), s.BorderWidth(1), s.BorderColor(s.Hex("#355079")),
						slideMatchTransition(mark),
					)
				})
				fg := func() s.Color {
					if activeFn() {
						return s.Hex("#9CC2FF")
					}
					return theme.TextSub
				}
				ui.Text(lbl).Style(s.TextColor(fg), s.FontSize(11.5), s.FontWeight(500), s.NoWrap(true), theme.TransColor)
			})
		}
	})
	return root
}

// GateBanner renders a task's inline gate approval card with animated CrychicUI buttons.
// Every choice keeps its exact server Label so accessibility and click targeting match.
func GateBanner(st *store.Store, g model.Gate) ui.Element {
	choices := g.Choices
	if len(choices) == 0 {
		choices = []model.GateChoice{{ID: "allow_once", Label: "批准一次"}, {ID: "reject_once", Label: "拒绝"}}
	}
	subtitle := g.Summary
	if subtitle == "" {
		subtitle = "该操作需要你的授权后才能继续执行"
	}
	return ui.Column().Style(
		s.Width(s.Fill), s.MarginX(16), s.MarginY(8),
		s.Enter(s.Opacity(0), s.Y(-10)),
		ui.Animate(&ui.Transition{Animation: theme.AnimEnter, Opacity: true, Pose: true}),
	).Children(func() {
		card := ui.Column().Style(
			s.Width(s.Fill), s.Background(s.Hex("#1B1810")), s.BorderWidth(1), s.BorderColor(s.Hex("#5B4622")),
			s.Radius(10), s.Padding(14), s.Gap(10),
		)
		card.Children(func() {
			ui.Row().Style(s.Gap(12), s.Align(s.Center), s.Width(s.Fill)).Children(func() {
				ui.Column().Style(s.Width(34), s.Height(34), s.Radius(9), s.Background(s.RGBA(230, 179, 90, 0.14)), s.Align(s.Center), s.Justify(s.Center)).Children(func() {
					theme.Icon("alert", 18, theme.Warn)
				})
				ui.Column().Style(s.Grow(1), s.Gap(3)).Children(func() {
					ui.Row().Style(s.Gap(8), s.Align(s.Center)).Children(func() {
						ui.Text(g.Title).Style(s.TextColor(theme.Text), s.FontSize(13.5), s.FontWeight(600))
						if g.RiskClass != "" {
							theme.Badge("风险 "+g.RiskClass, g.RiskClass)
						}
					})
					theme.TextLabel(subtitle, 12, theme.TextSub)
				})
			})
			ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center), s.Width(s.Fill)).Children(func() {
				theme.MonoText("digest "+shortDigest(g.ActionDigest), 10.5, theme.TextMute)
				ui.Row().Style(s.Gap(8), s.Align(s.Center)).Children(func() {
					for j, ch := range choices {
						if j >= 4 {
							break
						}
						cc := ch
						primary := j == 0 && cc.ID != "abort" && cc.ID != "reject_once" && cc.ID != "reject" && cc.ID != "cancel"
						if primary {
							button.Solid(cc.Label, func() { st.ResolveGate(g.ID, cc.ID, g.ActionDigest, g.Revision) }).
								Style(s.Radius(6), s.PaddingY(4))
						} else {
							button.Outline(cc.Label, func() { st.ResolveGate(g.ID, cc.ID, g.ActionDigest, g.Revision) }).
								Style(s.Radius(6), s.PaddingY(4))
						}
					}
				})
			})
		})
	})
}

func shortDigest(d string) string {
	if len(d) > 22 {
		return d[:22] + "…"
	}
	if d == "" {
		return "—"
	}
	return d
}

// PlanPanel renders the task's plan steps with animated rail colors and staggered marks.
func PlanPanel(stepsFn func() []model.PlanStep) {
	mappedFn := func() []agent.PlanStep {
		steps := stepsFn()
		mapped := make([]agent.PlanStep, 0, len(steps))
		for i, p := range steps {
			stState := agent.StepPending
			switch p.Status {
			case "done", "completed":
				stState = agent.StepDone
			case "running", "in_progress":
				stState = agent.StepRunning
			case "failed":
				stState = agent.StepFailed
			}
			mapped = append(mapped, agent.PlanStep{
				ID:    itoaLocal(i),
				Title: p.Title,
				State: stState,
			})
		}
		return mapped
	}
	ui.Dynamic(func() {
		if len(stepsFn()) == 0 {
			ui.Box().Style(s.PaddingY(4)).Children(func() {
				theme.Muted("Agent 首轮拆解后自动列出计划")
			})
			return
		}
		agent.Plan("本轮计划", mappedFn, agent.PlanOptions{Format: "%d / %d 已完成"}).Style(s.Width(s.Fill))
	})
}

// ToolCard renders a collapsible tool invocation row whose chevron rotates on a spring
// and whose body expands via animated height.
func ToolCard(name, argsText string, stateFn func() agent.StepState, defaultOpen bool) ui.Element {
	open := ui.NewSignal(defaultOpen)
	return agent.ToolCall(name, argsText, stateFn, open, agent.ToolCallOptions{
		Pending: "等待中", Running: "执行中", Done: "成功", Failed: "报错", Input: "参数 / 输入",
	}).Style(s.Width(s.Fill), s.Radius(8))
}

func itoaLocal(n int) string {
	if n == 0 {
		return "0"
	}
	b := [12]byte{}
	i := len(b)
	for n > 0 {
		i--
		b[i] = byte('0' + n%10)
		n /= 10
	}
	return string(b[i:])
}
