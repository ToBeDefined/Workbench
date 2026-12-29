package views

import (
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
	"wb/desktop/internal/store"
	"wb/desktop/internal/theme"
)

func DiffView(st *store.Store) {
	ui.Column().Style(s.Gap(12), s.Width(s.Fill)).Children(func() {
		theme.Panel(func() {
			ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center), s.Width(s.Fill)).Children(func() {
				ui.Dynamic(func() {
					tid := st.SelectedID.Get()
					if tid != "" {
						theme.CodeChip("任务 " + shortID(tid))
					} else {
						theme.CodeChip("指定工程目录 diff")
					}
				})
				ui.Row().Style(s.Gap(6)).Children(func() {
					ui.Dynamic(func() {
						l := st.DiffLayout.Get()
						theme.Pill("并排对比", l == "split", func() { st.DiffLayout.Set("split") })
						theme.Pill("统一视图", l == "unified", func() { st.DiffLayout.Set("unified") })
					})
					theme.Btn("重新加载 Diff", false, func() { st.LoadDiff() })
				})
			})
		})

		ui.Dynamic(func() {
			files := st.DiffFiles.Get()
			if len(files) == 0 {
				theme.EmptyState("当前范围没有未提交变更", "选择带有代码修改的任务或仓库后，这里会用原生 GPU Diff 组件展示逐行变更。若任务隔离在 worktree 中，请确认任务尚未合入或已切到正确分支。", "", nil)
				return
			}

			ui.Row().Style(s.Gap(12), s.Align(s.Start), s.Width(s.Fill)).Children(func() {
				ui.Column().Style(s.Background(theme.Card), s.BorderWidth(1), s.BorderColor(theme.Border), s.Radius(8), s.Width(268)).Children(func() {
					ui.Column().Style(s.PaddingX(12), s.PaddingY(10)).Children(func() {
						theme.SectionTitle("变更文件 (" + itoa(len(files)) + ")")
					})
					theme.Divider()
					ui.Dynamic(func() {
						files := st.DiffFiles.Get()
						curIdx := st.DiffSelIdx.Get()
						for fi := range files {
							f := files[fi]
							idxCopy := fi
							bg := s.RGBA(0, 0, 0, 0)
							if fi == curIdx {
								bg = theme.AccentBg
							}
							ui.Column().Style(s.Background(bg), s.BorderWidth(0, 0, 1, 0), s.BorderColor(theme.BorderSoft), s.PaddingX(10), s.PaddingY(8), s.Gap(3), s.Width(s.Fill)).Children(func() {
								theme.MonoText(trunc(f.Path, 32), 11, theme.Text)
								ui.Row().Style(s.Gap(10)).Children(func() {
									theme.TextLabel("+"+itoa(int(f.Additions)), 11, theme.Ok)
									theme.TextLabel("-"+itoa(int(f.Deletions)), 11, theme.Bad)
									theme.Badge(theme.StatusCN(f.Status), "muted")
								})
							}).OnClick(func() { st.DiffSelIdx.Set(idxCopy) })
						}
					})
				})

				ui.Column().Style(s.Grow(1), s.Gap(8)).Children(func() {
					ui.Dynamic(func() {
						files := st.DiffFiles.Get()
						idx := st.DiffSelIdx.Get()
						if idx < 0 || idx >= len(files) {
							idx = 0
						}
						f := files[idx]
						ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center), s.Width(s.Fill)).Children(func() {
							theme.MonoText(f.Path, 12, theme.Text)
							ui.Row().Style(s.Gap(10)).Children(func() {
								theme.TextLabel("+"+itoa(int(f.Additions)), 12, theme.Ok)
								theme.TextLabel("-"+itoa(int(f.Deletions)), 12, theme.Bad)
							})
						})
					})
					ui.Dynamic(func() {
						files := st.DiffFiles.Get()
						idx := st.DiffSelIdx.Get()
						if idx < 0 || idx >= len(files) {
							idx = 0
						}
						f := files[idx]
						ds := &editor.DiffState{
							Old:          editor.NewBuffer(f.OldContent),
							New:          editor.NewBuffer(f.NewContent),
							Layout:       diffLayoutOf(st.DiffLayout.Get()),
							ContextLines: 4,
							Theme:        theme.EditorTheme,
						}
						ui.Column().Style(s.Background(theme.CodeWell), s.BorderWidth(1), s.BorderColor(theme.Border), s.Radius(8), s.Height(580), s.Width(s.Fill)).Children(func() {
							editor.DiffView(ds).Style(s.Width(s.Fill), s.Height(s.Fill))
							ds.Refresh()
						})
					})
				})
			})
		})
	})
}

func diffLayoutOf(l string) editor.DiffLayout {
	if l == "unified" {
		return editor.DiffUnified
	}
	return editor.DiffSplit
}

func GatesView(st *store.Store) {
	ui.Column().Style(s.Gap(12), s.Width(s.Fill)).Children(func() {
		theme.Panel(func() {
			ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center)).Children(func() {
				theme.SectionTitle("全部门禁审批记录")
				theme.Btn("刷新门禁", false, func() { st.RefreshGates() })
			})
			ui.Dynamic(func() {
				gs := st.Gates.Get()
				if len(gs) == 0 {
					theme.Muted("当前没有门禁记录。")
					return
				}
				for _, g := range gs {
					renderGateRow(st, g)
				}
			})
		})
	})
}
