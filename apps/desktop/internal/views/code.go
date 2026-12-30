package views

import (
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
	"wb/desktop/internal/store"
	"wb/desktop/internal/theme"
)

func CodeView(st *store.Store) {
	ui.Column().Style(s.Gap(12), s.Width(s.Fill)).Children(func() {
		theme.Panel(func() {
			ui.Row().Style(s.Gap(8), s.Align(s.Center), s.Width(s.Fill)).Children(func() {
				ui.TextInput(st.Code.Root).Placeholder("工程根目录绝对路径，如 /Users/you/Git/project-a").Style(theme.InputBox, s.Grow(1), s.Height(34))
				theme.Btn("打开目录", true, func() { st.OpenCodeRoot(st.Code.Root.Get()) })
				theme.Btn("上级目录", false, func() { st.UpCodeDir() })
			})
			ui.Dynamic(func() {
				sub := st.Code.Subdir.Get()
				if sub == "" {
					theme.CodeChip("根目录 /")
				} else {
					theme.CodeChip("目录 /" + sub)
				}
			})
		})

		ui.Row().Style(s.Gap(12), s.Align(s.Start), s.Width(s.Fill)).Children(func() {
			// File tree
			ui.Column().Style(s.Background(theme.Card), s.BorderWidth(1), s.BorderColor(theme.Border), s.Radius(8), s.Width(280)).Children(func() {
				ui.Row().Style(s.PaddingX(12), s.PaddingY(10)).Children(func() {
					theme.SectionTitle("文件目录")
				})
				theme.Divider()
				ui.Dynamic(func() {
					selPath := st.Code.SelPath.Get()
					entries := st.Code.Entries.Get()
					if sErr := st.Code.TreeErr.Get(); sErr != "" {
						ui.Column().Style(s.Padding(10)).Children(func() { theme.TextLabel(sErr, 12, theme.Bad) })
						return
					}
					if len(entries) == 0 {
						ui.Column().Style(s.Padding(12)).Children(func() { theme.Muted("空目录或正在加载…") })
					}
					ui.Column().Style(s.MaxHeight(640)).Children(func() {
						ui.ScrollView().Style(s.Width(s.Fill), s.MaxHeight(640)).Children(func() {
							ui.Column().Style(s.Width(s.Fill)).Children(func() {
								for i := range entries {
									e := entries[i]
									name := e.Name
									fg := theme.Text
									if e.IsDir {
										name = name + "/"
										fg = theme.AccentFg
									}
									sel := !e.IsDir && e.Path == selPath
									bg := theme.Card
									if sel {
										bg = theme.AccentBg
									}
									ui.Column().Style(s.Background(bg), s.BorderWidth(0, 0, 1, 0), s.BorderColor(theme.BorderSoft), s.PaddingX(10), s.PaddingY(7), s.Width(s.Fill), s.Hover(s.Background(theme.HoverBg))).Children(func() {
										theme.MonoText(trunc(name, 32), 12, fg)
									}).OnClick(func() { st.EnterCodeEntry(e) })
								}
							})
						})
					})
				})
			})

			// Code editor view
			ui.Column().Style(s.Grow(1), s.Background(theme.CodeWell), s.BorderWidth(1), s.BorderColor(theme.Border), s.Radius(8), s.Padding(12), s.Gap(8)).Children(func() {
				ui.Dynamic(func() {
					if p := st.Code.SelPath.Get(); p != "" {
						truncated := st.Code.Truncated.Get()
						ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center)).Children(func() {
							theme.MonoText(p, 12, theme.AccentFg)
							if truncated {
								theme.Badge("大文件预览已截断至 512KB", "warn")
							}
						})
					} else {
						theme.Muted("从左侧选择任意代码文件查看")
					}
				})
				ui.Dynamic(func() {
					es := st.Code.EditorState.Get()
					if es == nil {
						ui.Column().Style(s.Height(540), s.Align(s.Center), s.Justify(s.Center)).Children(func() {
							theme.Muted("原生代码查看器（只读沙箱、语法高亮、行号），不会修改任何工程文件。")
						})
						return
					}
					es.Theme = theme.EditorTheme
					ui.Column().Style(s.Height(580), s.Width(s.Fill)).Children(func() {
						editor.View(es).Style(s.Width(s.Fill), s.Height(s.Fill))
						es.Refresh()
					})
				})
			})
		})
	})
}
