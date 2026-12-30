package views

import (
	"strings"

	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/markdown"
	"wb/desktop/internal/model"
	"wb/desktop/internal/store"
	"wb/desktop/internal/theme"
)

func SessionTab(st *store.Store) {
	ui.Row().Style(s.Width(s.Fill), s.Height(s.Fill), s.Align(s.Start)).Children(func() {
		// Left: conversation / event timeline + pinned composer at bottom
		ui.Column().Style(s.Grow(1), s.Height(s.Fill)).Children(func() {
			ui.Column().Style(s.Grow(1), s.Width(s.Fill)).Children(func() {
				ui.ScrollView().Style(s.Width(s.Fill), s.Height(s.Fill)).Children(func() {
					ui.Column().Style(s.Padding(18), s.Gap(12), s.Width(s.Fill)).Children(func() {
						// Goal block
						ui.Dynamic(func() {
							obj := st.Ledger.Get().Task.Objective
							ui.Row().Style(s.Background(theme.BgTop), s.BorderWidth(1), s.BorderColor(theme.Border), s.Radius(8), s.Padding(12), s.Gap(10), s.Width(s.Fill)).Children(func() {
								theme.Icon("zap", 16, theme.AccentFg).Style(s.PaddingY(1))
								ui.Column().Style(s.Grow(1), s.Gap(4)).Children(func() {
									theme.Dim("任务目标")
									ui.Text(obj).Style(s.TextColor(theme.Text), s.FontSize(13))
								})
							})
						})

						ui.Dynamic(func() {
							items := st.TV.Timeline.Get()
							if len(items) == 0 {
								theme.Muted("等待 Agent 首轮输出…")
							}
							for i := range items {
								tlItem(st, items[i])
							}
						})

						ui.Dynamic(func() {
							stream := st.StreamText.Get()
							if stream != "" {
								ui.Row().Style(s.Background(theme.Card), s.BorderWidth(1), s.BorderColor(s.Hex("#263A5C")), s.Radius(10), s.Padding(14), s.Gap(10), s.Width(s.Fill)).Children(func() {
									theme.Icon("sparkles", 15, theme.AccentFg).Style(s.PaddingY(2))
									ui.Column().Style(s.Grow(1), s.Width(s.Fill)).Children(func() {
										markdown.View(stream, &markdown.Options{Theme: theme.MarkdownTheme})
									})
								})
							}
						})
					})
				})
			})

			// Pinned bottom steer / conversation composer
			ui.Column().Style(s.Background(theme.Bg), s.BorderWidth(1, 0, 0, 0), s.BorderColor(theme.Border), s.PaddingX(16), s.PaddingY(10), s.Gap(7)).Children(func() {
				ui.TextArea(st.SteerText).Placeholder("给这个任务补充指令、纠正方向或追加要求…").Style(theme.InputBox, s.Width(s.Fill), s.Height(62))
				ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center), s.Width(s.Fill)).Children(func() {
					ui.Dynamic(func() {
						sm := st.SteerMode.Get()
						ui.Row().Style(s.Gap(5)).Children(func() {
							theme.Pill("自动排队", sm == "auto", func() { st.SteerMode.Set("auto") }).Style(s.PaddingY(3))
							theme.Pill("立即插话 steer", sm == "steer", func() { st.SteerMode.Set("steer") }).Style(s.PaddingY(3))
							theme.Pill("打断 interrupt", sm == "interrupt", func() { st.SteerMode.Set("interrupt") }).Style(s.PaddingY(3))
						})
					})
					theme.BtnIcon("send", "发送插话", true, func() { st.SubmitSteer() })
				})
			})
		})

		// Right inspector column
		ui.Column().Style(s.Width(292), s.Height(s.Fill), s.Background(theme.BgSide), s.BorderWidth(0, 0, 0, 1), s.BorderColor(theme.Border)).Children(func() {
			ui.ScrollView().Style(s.Width(s.Fill), s.Height(s.Fill)).Children(func() {
				ui.Column().Style(s.Padding(14), s.Gap(14), s.Width(s.Fill)).Children(func() {
					// Plan checklist
					ui.Column().Style(s.Gap(8)).Children(func() {
						ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center)).Children(func() {
							theme.SectionTitle("本轮计划")
							ui.Dynamic(func() {
								thm := st.Ledger.Get()
								doneN := 0
								for _, p := range thm.Plan {
									if p.Status == "done" {
										doneN++
									}
								}
								theme.Dim(itoa(doneN) + "/" + itoa(len(thm.Plan)))
							})
						})
						ui.Dynamic(func() {
							plan := st.Ledger.Get().Plan
							if len(plan) == 0 {
								theme.Muted("agent 首轮拆解后自动列出")
							}
							for _, p := range plan {
								pi := p
								ic := "clock"
								col := theme.TextMute
								if pi.Status == "done" {
									ic, col = "check-circle", theme.Ok
								} else if pi.Status == "running" {
									ic, col = "zap", theme.AccentFg
								}
								ui.Row().Style(s.Gap(7), s.Align(s.Start), s.PaddingY(2)).Children(func() {
									theme.Icon(ic, 13, col).Style(s.PaddingY(1))
									ui.Text(trunc(pi.Title, 30)).Style(s.TextColor(theme.Text), s.FontSize(12))
								})
							}
						})
					})

					theme.Divider()

					// Contract / environment facts
					ui.Column().Style(s.Gap(7)).Children(func() {
						theme.SectionTitle("环境与执行参数")
						ui.Dynamic(func() {
							t := st.Ledger.Get().Task
							theme.KV("隔离方式", orText(t.IsolationMode, "auto"))
							theme.KV("自主档位", orText(t.AutonomyProfile, "A2"))
							theme.KV("保护文件", orText(strings.Join(t.ProtectedPaths, ", "), "默认验收脚本保护"))
							if len(t.VerifyCommands) > 0 {
								theme.Dim("独立验收命令")
								for i, c := range t.VerifyCommands {
									if i >= 4 {
										break
									}
									ui.Column().Style(s.Background(theme.Bg), s.BorderWidth(1), s.BorderColor(theme.BorderSoft), s.Radius(4), s.PaddingX(7), s.PaddingY(4), s.MarginY(2)).Children(func() {
										theme.MonoText(trunc(c, 32), 10.5, theme.TextSub)
									})
								}
							}
						})
					})

					theme.Divider()

					// Latest verification summary
					ui.Column().Style(s.Gap(7)).Children(func() {
						theme.SectionTitle("最近一次独立验收")
						ui.Dynamic(func() {
							vs := st.Ledger.Get().Verifications
							if len(vs) == 0 {
								theme.Muted("尚未触发独立验收")
							} else {
								v := vs[0]
								theme.StatusBadge(v.Status)
								theme.TextLabel(trunc(v.Verification.Summary, 70), 11.5, theme.TextSub)
							}
						})
					})
				})
			})
		})
	})
}

func orText(v, def string) string {
	if v == "" {
		return def
	}
	return v
}

func tlItem(st *store.Store, it model.TimelineItem) {
	switch it.Kind {
	case "agent":
		ui.Column().Style(s.Width(s.Fill), s.PaddingY(8), s.Gap(8), s.BorderWidth(0, 0, 1, 0), s.BorderColor(theme.BorderSoft)).Children(func() {
			ui.Row().Style(s.Gap(6), s.Align(s.Center)).Children(func() {
				theme.Icon("sparkles", 13, theme.AccentFg)
				theme.TextLabel("Agent", 11.5, theme.AccentFg)
			})
			ui.Column().Style(s.Width(s.Fill)).Children(func() {
				markdown.View(it.Text, &markdown.Options{Theme: theme.MarkdownTheme})
			})
		})
	case "user":
		ui.Row().Style(s.Width(s.Fill), s.Background(s.Hex("#152238")), s.BorderWidth(1), s.BorderColor(s.Hex("#24406B")), s.Radius(10), s.Padding(12), s.Gap(10), s.Align(s.Start)).Children(func() {
			theme.Icon("message", 14, theme.AccentFg).Style(s.PaddingY(2))
			ui.Column().Style(s.Grow(1), s.Gap(4)).Children(func() {
				theme.TextLabel(it.Title, 11, theme.AccentFg)
				ui.Text(it.Text).Style(s.TextColor(theme.Text), s.FontSize(12.5), s.LineHeight(1.5))
			})
		})
	case "tool":
		ui.Row().Style(s.Width(s.Fill), s.Background(theme.BgSide), s.BorderWidth(1), s.BorderColor(theme.BorderSoft), s.Radius(6), s.PaddingX(11), s.PaddingY(7), s.Gap(8), s.Align(s.Center)).Children(func() {
			theme.Icon("terminal", 13, theme.TextMute)
			theme.MonoText(trunc(it.Title, 18), 11.5, theme.Text)
			theme.MonoText(trunc(it.Text, 60), 11, theme.TextSub)
		})
	default:
		fg, _ := theme.ToneColors(it.Tone)
		ic := it.Icon
		if ic == "" {
			switch it.Tone {
			case "bad":
				ic = "alert"
			case "ok":
				ic = "check-circle"
			default:
				ic = "clock"
			}
		}
		bg, bd := theme.BgTop, theme.BorderSoft
		if it.Tone == "bad" || it.Kind == "tool_err" {
			bg = s.Hex("#24161C")
			bd = s.Hex("#48252F")
			fg = theme.Bad
		}
		ui.Row().Style(s.Width(s.Fill), s.Gap(10), s.Align(s.Start), s.Padding(12), s.Background(bg), s.BorderWidth(1), s.BorderColor(bd), s.Radius(8)).Children(func() {
			theme.Icon(ic, 14, fg).Style(s.PaddingY(1))
			ui.Column().Style(s.Grow(1), s.Gap(4)).Children(func() {
				theme.TextLabel(it.Title, 12, fgOrText(fg, it.Tone))
				if it.Text != "" && it.Text != it.Title {
					theme.TextLabel(trunc(it.Text, 160), 11.5, theme.TextSub)
				}
			})
		})
	}
}

func fgOrText(fg s.Color, tone string) s.Color {
	if tone == "bad" {
		return s.Hex("#FF9AA2")
	}
	return theme.Text
}
