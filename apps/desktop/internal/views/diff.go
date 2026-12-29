package views

import (

	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
	s "github.com/egoist/mygo/style"
		"wb/desktop/internal/store"
	"wb/desktop/internal/theme"
)

func DiffView(st *store.Store) {
	ui.Column().Style(s.Gap(12), s.Width(s.Fill)).Children(func() {
		ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center)).Children(func() {
			theme.Title("代码变更 Diff（原生 GPU DiffView）")
			ui.Row().Style(s.Gap(6)).Children(func() {
				ui.Dynamic(func() {
					l := st.DiffLayout.Get()
					theme.Pill("并排对比", l == "split", func() { st.DiffLayout.Set("split") })
					theme.Pill("统一视图", l == "unified", func() { st.DiffLayout.Set("unified") })
				})
				theme.Btn("重新加载 Diff", false, func() { st.LoadDiff() })
			})
		})

		ui.Dynamic(func() {
			files := st.DiffFiles.Get()
			if len(files) == 0 {
				theme.Panel(func() {
					theme.Muted("当前工作区无未提交变更（或尚未选择任务）。在「单任务驾驶舱」点击「查看代码 Diff」查看具体任务的改动。")
				})
				return
			}

			ui.Row().Style(s.Gap(12), s.Align(s.Start)).Children(func() {
				ui.Column().Style(theme.CardBox, s.Width(250), s.Gap(4)).Children(func() {
					theme.SectionTitle("变更文件 ("+itoa(len(files))+")")
					for fi := range files {
						f := files[fi]
						idxCopy := fi
						theme.Btn(trunc(f.Path, 22)+" (+"+itoa(int(f.Additions))+")", fi == st.DiffSelIdx.Get(), func() {
							st.DiffSelIdx.Set(idxCopy)
						})
					}
				})

				ui.Column().Style(theme.CardBox, s.Grow(1), s.Gap(6)).Children(func() {
					idx := st.DiffSelIdx.Get()
					if idx < 0 || idx >= len(files) { idx = 0 }
					f := files[idx]
					theme.SectionTitle(f.Path+"  (+"+itoa(int(f.Additions))+" / -"+itoa(int(f.Deletions))+")")
					ds := &editor.DiffState{
						Old:         editor.NewBuffer(f.OldContent),
						New:         editor.NewBuffer(f.NewContent),
						Layout:      diffLayoutOf(st.DiffLayout.Get()),
						ContextLines: 4,
					}
					ui.Column().Style(s.Height(520), s.Width(s.Fill)).Children(func() {
						editor.DiffView(ds)
					})
				})
			})
		})
	})
}

func diffLayoutOf(l string) editor.DiffLayout {
	if l == "unified" { return editor.DiffUnified }
	return editor.DiffSplit
}

func GatesView(st *store.Store) {
	ui.Column().Style(s.Gap(10), s.Width(s.Fill)).Children(func() {
		theme.Title("门禁列表")
		ui.Dynamic(func() {
			gs := st.Gates.Get()
			if len(gs) == 0 { theme.Muted("当前没有门禁记录（切到此页会自动拉取 gate.list）") }
			for _, g := range gs {
				gi := g
				theme.Panel(func() {
					ui.Row().Style(s.Justify(s.SpaceBetween)).Children(func() {
						theme.SectionTitle(gi.Title)
						theme.Badge(gi.Status, theme.StatusTone(gi.Status))
					})
					theme.Muted(gi.Summary)
					if gi.Status == "open" {
						for _, ch := range gi.Choices {
							cc := ch
							theme.Btn(cc.Label, cc.ID == "allow_once", func() { st.ResolveGate(gi.ID, cc.ID, gi.ActionDigest, gi.Revision) })
						}
					}
				})
			}
		})
	})
}
