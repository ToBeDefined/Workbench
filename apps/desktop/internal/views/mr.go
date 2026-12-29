package views

import (
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
	"wb/desktop/internal/store"
	"wb/desktop/internal/theme"
)

func MRView(st *store.Store) {
	ui.Column().Style(s.Gap(14), s.Width(s.Fill)).Children(func() {
		ui.Row().Style(s.Gap(14), s.Align(s.Start), s.Width(s.Fill)).Children(func() {
			// Left: project picker + MR list
			ui.Column().Style(s.Width(360), s.Gap(12)).Children(func() {
				theme.Panel(func() {
					theme.SectionTitle("项目与合并请求")
					ui.Dynamic(func() {
						cfg := st.MR.Config.Get()
						if cfg.HasToken {
							theme.Badge("GitLab Token 已配置", "ok")
						} else {
							theme.Badge("未配置 GitLab Token", "warn")
						}
					})
					ui.Column().Style(s.Gap(5)).Children(func() {
						theme.Dim("GitLab 项目 ID（数字）")
						ui.TextInput(st.MR.ProjectID).Placeholder("例如 12345").Style(theme.InputBox, s.Width(s.Fill), s.Height(32))
					})
					ui.Column().Style(s.Gap(5)).Children(func() {
						theme.Dim("按名称搜索你有权限的项目")
						ui.Row().Style(s.Gap(6)).Children(func() {
							ui.TextInput(st.MR.Search).Placeholder("输入项目名关键字").Style(theme.InputBox, s.Grow(1), s.Height(32))
							theme.BtnSmall("搜索项目", false, func() { st.LoadGitLabProjects() })
						})
					})
					ui.Dynamic(func() {
						projs := st.MR.Projects.Get()
						for i := 0; i < minInt(len(projs), 6); i++ {
							p := projs[i]
							idStr := itoa64(p.ID)
							theme.BtnSmall(p.PathWithNamespace+"  (#"+idStr+")", false, func() {
								st.MR.ProjectID.Set(idStr)
								st.MR.Projects.Set(nil)
								st.LoadGitLabMrs()
							})
						}
					})
					ui.Dynamic(func() {
						sf := st.MR.StateFilter.Get()
						ui.Row().Style(s.Gap(4)).Children(func() {
							theme.Pill("开启中", sf == "opened", func() { st.MR.StateFilter.Set("opened") })
							theme.Pill("已合并", sf == "merged", func() { st.MR.StateFilter.Set("merged") })
							theme.Pill("已关闭", sf == "closed", func() { st.MR.StateFilter.Set("closed") })
							theme.Pill("全部", sf == "all", func() { st.MR.StateFilter.Set("all") })
						})
					})
					ui.Dynamic(func() {
						lbl := "加载 MR 列表"
						if st.MR.Loading.Get() {
							lbl = "正在加载…"
						}
						theme.Btn(lbl, true, func() { st.LoadGitLabMrs() })
					})
				})

				theme.Panel(func() {
					ui.Dynamic(func() {
						list := st.MR.List.Get()
						theme.SectionTitle("MR 列表 (" + itoa(len(list)) + ")")
						if len(list) == 0 {
							theme.Muted("输入项目 ID 后点「加载 MR 列表」，或先在「连接与设置」里确认 GitLab 地址与 Token 可用。")
						}
						for i := 0; i < minInt(len(list), 25); i++ {
							m := list[i]
							idx := i
							sel := idx == st.MR.SelIdx.Get()
							bg := theme.Card
							if sel {
								bg = theme.AccentBg
							}
							ui.Column().Style(s.Background(bg), s.Padding(8), s.Gap(4), s.BorderWidth(0, 0, 1, 0), s.BorderColor(theme.BorderSoft), s.Width(s.Fill)).Children(func() {
								ui.Row().Style(s.Gap(6), s.Align(s.Center)).Children(func() {
									theme.CodeChip("!" + itoa64(m.IID))
									if m.Draft {
										theme.Badge("Draft", "warn")
									}
								})
								theme.TextLabel(trunc(m.Title, 38), 12, theme.Text)
								theme.MonoText(trunc(m.SourceBranch, 30), 11, theme.TextMute)
							}).OnClick(func() { st.SelectMR(idx) })
						}
					})
				})
			})

			// Right: selected MR details + diff + create draft MR
			ui.Column().Style(s.Grow(1), s.Gap(12)).Children(func() {
				theme.Panel(func() {
					ui.Dynamic(func() {
						title := st.MR.DetailTitle.Get()
						if title == "" {
							theme.Muted("从左侧选择一个 MR 查看原生 Diff。创建 Draft MR 请见下方表单。")
						} else {
							theme.SectionTitle(trunc(title, 70))
							theme.TextLabel(trunc(st.MR.DetailDesc.Get(), 260), 12, theme.TextSub)
							theme.MonoText(st.MR.WebURL.Get(), 11, theme.AccentFg)
						}
					})
				})

				theme.Panel(func() {
					ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center)).Children(func() {
						theme.SectionTitle("MR 文件 Diff")
						ui.Dynamic(func() {
							l := st.MR.DiffLayout.Get()
							ui.Row().Style(s.Gap(6)).Children(func() {
								theme.Pill("并排", l == "split", func() { st.MR.DiffLayout.Set("split") })
								theme.Pill("统一", l == "unified", func() { st.MR.DiffLayout.Set("unified") })
							})
						})
					})
					ui.Dynamic(func() {
						files := st.MR.Files.Get()
						if len(files) == 0 {
							theme.Muted("选择 MR 后自动拉取变更文件并展开为原生 DiffView。")
							return
						}
						ui.Row().Style(s.Gap(8)).Children(func() {
							for fi := range files {
								if fi >= 12 {
									break
								}
								f := files[fi]
								iCopy := fi
								shortName := f.Path
								if len(shortName) > 20 {
									shortName = "…" + shortName[len(shortName)-19:]
								}
								theme.Pill(shortName, iCopy == st.MR.DiffSelIdx.Get(), func() { st.MR.DiffSelIdx.Set(iCopy) })
							}
						})
						ui.Dynamic(func() {
							files := st.MR.Files.Get()
							idx := st.MR.DiffSelIdx.Get()
							if idx < 0 || idx >= len(files) {
								idx = 0
							}
							f := files[idx]
							ds := &editor.DiffState{
								Old:          editor.NewBuffer(f.OldContent),
								New:          editor.NewBuffer(f.NewContent),
								Layout:       diffLayoutOf(st.MR.DiffLayout.Get()),
								ContextLines: 4,
								Theme:        theme.EditorTheme,
							}
							ui.Column().Style(s.Background(theme.CodeWell), s.BorderWidth(1), s.BorderColor(theme.Border), s.Radius(8), s.Height(420), s.Width(s.Fill)).Children(func() {
								editor.DiffView(ds).Style(s.Width(s.Fill), s.Height(s.Fill))
								ds.Refresh()
							})
						})
					})
				})

				theme.Panel(func() {
					theme.SectionTitle("创建 GitLab Draft MR（绝不自动合并）")
					ui.Row().Style(s.Gap(8)).Children(func() {
						ui.TextInput(st.MR.DraftSource).Placeholder("源分支 feature/...").Style(theme.InputBox, s.Grow(1), s.Height(32))
						ui.TextInput(st.MR.DraftTarget).Placeholder("目标分支（默认 main）").Style(theme.InputBox, s.Grow(1), s.Height(32))
					})
					ui.TextInput(st.MR.DraftTitle).Placeholder("MR 标题（会自动加 Draft: 前缀）").Style(theme.InputBox, s.Width(s.Fill), s.Height(32))
					ui.TextArea(st.MR.DraftDesc).Placeholder("变更说明、测试证据与风险点（可选）").Style(theme.InputBox, s.Width(s.Fill), s.Height(64))
					ui.Row().Style(s.Gap(10), s.Align(s.Center)).Children(func() {
						ui.Dynamic(func() {
							lbl := "创建 Draft MR"
							if st.MR.DraftBusy.Get() {
								lbl = "正在创建…"
							}
							theme.Btn(lbl, true, func() { st.CreateDraftMR() })
						})
						ui.Dynamic(func() {
							if r := st.MR.DraftResult.Get(); r != "" {
								theme.TextLabel(r, 12, theme.AccentFg)
							}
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
