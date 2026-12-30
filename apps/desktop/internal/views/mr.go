package views

import (
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
	"wb/desktop/internal/store"
	"wb/desktop/internal/theme"
)

// CreateDraftMRDialog creates a Draft MR from inside a task's Changes tab (or globally).
func CreateDraftMRDialog(st *store.Store) {
	theme.Modal(st.TV.DraftMROpen, 600, func() {
		ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center)).Children(func() {
			ui.Row().Style(s.Gap(8), s.Align(s.Center)).Children(func() {
				theme.Icon("pr", 16, theme.AccentFg)
				theme.Title("创建 Draft MR")
			})
			theme.BtnGhost("x", "", func() { st.TV.DraftMROpen.Set(false) })
		})
		theme.Muted("仅创建 Draft 草稿评审，绝不自动合并")
		ui.Column().Style(s.Gap(5)).Children(func() {
			theme.Dim("GitLab 项目 ID")
			ui.TextInput(st.MR.ProjectID).Placeholder("例如 12345").Style(theme.InputBox, s.Width(s.Fill), s.Height(33), s.FontSize(12))
		})
		ui.Row().Style(s.Gap(12)).Children(func() {
			ui.Column().Style(s.Grow(1), s.Gap(5)).Children(func() {
				theme.Dim("源分支")
				ui.TextInput(st.MR.DraftSource).Placeholder("feature/...").Style(theme.InputBox, s.Width(s.Fill), s.Height(33), s.FontSize(12))
			})
			ui.Column().Style(s.Grow(1), s.Gap(5)).Children(func() {
				theme.Dim("目标分支")
				ui.TextInput(st.MR.DraftTarget).Placeholder("main").Style(theme.InputBox, s.Width(s.Fill), s.Height(33), s.FontSize(12))
			})
		})
		ui.Column().Style(s.Gap(5)).Children(func() {
			theme.Dim("标题")
			ui.TextInput(st.MR.DraftTitle).Placeholder("MR 标题").Style(theme.InputBox, s.Width(s.Fill), s.Height(33), s.FontSize(12))
		})
		ui.TextArea(st.MR.DraftDesc).Placeholder("变更说明与测试证据（可选）").Style(theme.InputBox, s.Width(s.Fill), s.Height(84), s.FontSize(12))
		ui.Dynamic(func() {
			if r := st.MR.DraftResult.Get(); r != "" {
				theme.TextLabel(r, 12, theme.AccentFg)
			}
		})
		theme.Divider()
		ui.Row().Style(s.Justify(s.End), s.Gap(8)).Children(func() {
			theme.Btn("取消", false, func() { st.TV.DraftMROpen.Set(false) })
			ui.Dynamic(func() {
				lbl := "创建 Draft MR"
				if st.MR.DraftBusy.Get() {
					lbl = "正在创建…"
				}
				theme.BtnIcon("pr", lbl, true, func() { st.CreateDraftMR() })
			})
		})
	})
}

// MRGlobalView is the global MR browser utility (linked tasks also show MR Diff inside their Changes tab).
func MRGlobalView(st *store.Store) {
	ui.Column().Style(s.Gap(12), s.Width(s.Fill)).Children(func() {
		theme.Panel(func() {
			ui.Row().Style(s.Gap(8), s.Align(s.Center)).Children(func() {
				ui.TextInput(st.MR.ProjectID).Placeholder("项目 ID").Style(theme.InputBox, s.Width(110), s.Height(32))
				ui.TextInput(st.MR.Search).Placeholder("按名称搜索项目…").Style(theme.InputBox, s.Width(200), s.Height(32))
				theme.BtnSmall("搜索项目", false, func() { st.LoadGitLabProjects() })
				ui.Dynamic(func() {
					sf := st.MR.StateFilter.Get()
					ui.Row().Style(s.Gap(4)).Children(func() {
						theme.Pill("开启", sf == "opened", func() { st.MR.StateFilter.Set("opened") }).Style(s.PaddingY(4))
						theme.Pill("合并", sf == "merged", func() { st.MR.StateFilter.Set("merged") }).Style(s.PaddingY(4))
						theme.Pill("全部", sf == "all", func() { st.MR.StateFilter.Set("all") }).Style(s.PaddingY(4))
					})
				})
				theme.Btn("加载 MR", true, func() { st.LoadGitLabMrs() }).Style(s.PaddingY(5))
			})
			ui.Dynamic(func() {
				for i := 0; i < minInt(len(st.MR.Projects.Get()), 6); i++ {
					p := st.MR.Projects.Get()[i]
					idStr := itoa64(p.ID)
					theme.BtnSmall(p.PathWithNamespace, false, func() {
						st.MR.ProjectID.Set(idStr)
						st.MR.Projects.Set(nil)
						st.LoadGitLabMrs()
					})
				}
			})
		})

		ui.Row().Style(s.Gap(12), s.Align(s.Start)).Children(func() {
			theme.Panel(func() {
				ui.Column().Style(s.Width(310)).Children(func() {
					theme.SectionTitle("MR 列表")
					ui.Dynamic(func() {
						list := st.MR.List.Get()
						for i := 0; i < minInt(len(list), 30); i++ {
							m := list[i]
							idx := i
							sel := idx == st.MR.SelIdx.Get()
							bg := theme.Card
							if sel {
								bg = theme.AccentSoft
							}
							ui.Column().Style(s.Background(bg), s.Padding(8), s.Gap(3), s.BorderWidth(0, 0, 1, 0), s.BorderColor(theme.BorderSoft), s.Width(s.Fill), s.Hover(s.Background(theme.HoverBg))).Children(func() {
								ui.Row().Style(s.Gap(5)).Children(func() {
									theme.CodeChip("!" + itoa64(m.IID))
									if m.Draft {
										theme.Badge("Draft", "warn")
									}
								})
								theme.TextLabel(trunc(m.Title, 32), 12, theme.Text)
							}).OnClick(func() { st.SelectMR(idx) })
						}
					})
				})
			})

			ui.Column().Style(s.Grow(1), s.Gap(8)).Children(func() {
				ui.Dynamic(func() {
					if t := st.MR.DetailTitle.Get(); t != "" {
						ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center)).Children(func() {
							theme.SectionTitle(trunc(t, 50))
							theme.BtnSmall("打开创建 Draft MR", false, func() { st.TV.DraftMROpen.Set(true) })
						})
					}
				})
				ui.Dynamic(func() {
					files := st.MR.Files.Get()
					if len(files) == 0 {
						theme.Muted("选择左侧 MR 查看变更 Diff。")
						return
					}
					selIdx := st.MR.DiffSelIdx.Get()
					layout := st.MR.DiffLayout.Get()
					if selIdx < 0 || selIdx >= len(files) {
						selIdx = 0
					}
					f := files[selIdx]
					ds := &editor.DiffState{
						Old:          editor.NewBuffer(f.OldContent),
						New:          editor.NewBuffer(f.NewContent),
						Layout:       diffLayoutOf(layout),
						ContextLines: 4,
						Theme:        theme.EditorTheme,
					}
					ui.Column().Style(s.Gap(8)).Children(func() {
						ui.Row().Style(s.Gap(4)).Children(func() {
							for fi := range files {
								if fi >= 10 {
									break
								}
								iCopy := fi
								theme.Pill(baseName(files[fi].Path), fi == selIdx, func() { st.MR.DiffSelIdx.Set(iCopy) }).Style(s.PaddingX(7), s.PaddingY(3))
							}
						})
						ui.Column().Style(s.Background(theme.CodeWell), s.BorderWidth(1), s.BorderColor(theme.Border), s.Radius(8), s.Height(540)).Children(func() {
							editor.DiffView(ds).Style(s.Width(s.Fill), s.Height(s.Fill))
							ds.Refresh()
						})
					})
				})
			})
		})
	})
}

func itoa64(n int64) string {
	if n == 0 {
		return "0"
	}
	digits := []byte{}
	for n > 0 {
		digits = append([]byte{byte('0' + n%10)}, digits...)
		n /= 10
	}
	return string(digits)
}
