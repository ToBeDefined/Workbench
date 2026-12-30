package views

import (
	"strings"

	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
	"wb/desktop/internal/model"
	"wb/desktop/internal/store"
	"wb/desktop/internal/theme"
)

func ChangesTab(st *store.Store) {
	ui.Column().Style(s.Width(s.Fill), s.Height(s.Fill)).Children(func() {
		// Changes toolbar
		ui.Row().Style(s.PaddingX(14), s.PaddingY(7), s.Gap(8), s.Align(s.Center), s.Justify(s.SpaceBetween), s.BorderWidth(0, 0, 1, 0), s.BorderColor(theme.BorderSoft), s.Width(s.Fill)).Children(func() {
			ui.Row().Style(s.Gap(6), s.Align(s.Center)).Children(func() {
				ui.Dynamic(func() {
					src := st.TV.ChangesSource.Get()
					theme.SmallIconBtn("diff", "工作区 Diff", src != "mr", func() {
						st.TV.ChangesSource.Set("local")
						st.LoadDiffFor(st.SelectedID.Get())
					})
					theme.SmallIconBtn("pr", "关联 MR Diff", src == "mr", func() {
						st.TV.ChangesSource.Set("mr")
						if st.MR.ProjectID.Get() == "" {
							st.MR.ProjectID.Set("42")
						}
					})
				})
				ui.Dynamic(func() {
					if st.TV.ChangesSource.Get() == "mr" {
						list := st.MR.List.Get()
						mrSel := st.MR.SelIdx.Get()
						ui.Row().Style(s.Gap(5), s.Align(s.Center)).Children(func() {
							ui.TextInput(st.MR.ProjectID).Placeholder("项目 ID").Style(theme.InputBox, s.Width(90), s.Height(27))
							theme.BtnSmall("加载 MR", false, func() { st.LoadGitLabMrs() })
							for i := 0; i < minInt(len(list), 5); i++ {
								m := list[i]
								iCopy := i
								theme.Pill("!"+itoa64(m.IID), iCopy == mrSel, func() { st.SelectMR(iCopy) }).Style(s.PaddingX(7), s.PaddingY(3))
							}
						})
					}
				})
			})
			ui.Row().Style(s.Gap(7), s.Align(s.Center)).Children(func() {
				ui.Dynamic(func() {
					l := st.DiffLayout.Get()
					theme.SmallIconBtn("list", "并排", l == "split", func() { st.DiffLayout.Set("split"); st.MR.DiffLayout.Set("split") })
					theme.SmallIconBtn("diff", "统一", l == "unified", func() { st.DiffLayout.Set("unified"); st.MR.DiffLayout.Set("unified") })
				})
				theme.BtnIcon("pr", "创建 Draft MR", false, func() { st.TV.DraftMROpen.Set(true) }).Style(s.PaddingY(4))
			})
		})

		// Split file list + full-height native DiffView
		ui.Row().Style(s.Grow(1), s.Height(s.Fill), s.Width(s.Fill)).Children(func() {
			ui.Column().Style(s.Width(248), s.Height(s.Fill), s.Background(theme.BgSide), s.BorderWidth(0, 0, 0, 1), s.BorderColor(theme.Border)).Children(func() {
				ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center), s.PaddingX(12), s.PaddingY(9)).Children(func() {
					ui.Dynamic(func() {
						n := len(currentChangeFiles(st))
						theme.Dim("变更文件 " + itoa(n))
					})
				})
				ui.Column().Style(s.Height(1), s.Background(theme.BorderSoft)).Children(func() {})
				ui.Column().Style(s.Grow(1)).Children(func() {
					ui.ScrollView().Style(s.Width(s.Fill), s.Height(s.Fill)).Children(func() {
						ui.Column().Style(s.Width(s.Fill)).Children(func() {
							ui.Dynamic(func() {
								files := currentChangeFiles(st)
								selIdx := currentChangeSel(st)
								for i, f := range files {
									fc := f
									idx := i
									bg := s.RGBA(0, 0, 0, 0)
									if idx == selIdx {
										bg = theme.AccentSoft
									}
									ui.Column().Style(s.Background(bg), s.PaddingX(11), s.PaddingY(8), s.Gap(3), s.BorderWidth(0, 0, 1, 0), s.BorderColor(theme.BorderSoft), s.Width(s.Fill), s.Hover(s.Background(theme.HoverBg))).Children(func() {
										ui.Row().Style(s.Gap(6), s.Align(s.Center)).Children(func() {
											theme.Icon("file", 12, theme.TextSub)
											theme.MonoText(trunc(baseName(fc.Path), 22), 11.5, theme.Text)
										})
										ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center)).Children(func() {
											ui.Row().Style(s.Gap(6)).Children(func() {
												theme.TextLabel("+"+itoa(int(fc.Additions)), 10.5, theme.Ok)
												theme.TextLabel("-"+itoa(int(fc.Deletions)), 10.5, theme.Bad)
											})
											theme.Badge(theme.StatusCN(fc.Status), "muted")
										})
									}).OnClick(func() {
										if st.TV.ChangesSource.Get() == "mr" {
											st.MR.DiffSelIdx.Set(idx)
										} else {
											st.DiffSelIdx.Set(idx)
										}
									})
								}
							})
						})
					})
				})
			})

			ui.Column().Style(s.Grow(1), s.Height(s.Fill)).Children(func() {
				ui.Dynamic(func() {
					files := currentChangeFiles(st)
					if len(files) == 0 {
						theme.EmptyState("diff", "当前没有代码改动", "任务在隔离工作区或当前目录产生未提交变更后会显示在这里。", "刷新 Diff", func() {
							if st.TV.ChangesSource.Get() == "mr" {
								st.LoadGitLabMrs()
							} else {
								st.LoadDiffFor(st.SelectedID.Get())
							}
						})
						return
					}
					idx := currentChangeSel(st)
					if idx < 0 || idx >= len(files) {
						idx = 0
					}
					f := files[idx]
					layout := st.DiffLayout.Get()
					ui.Column().Style(s.Grow(1), s.Height(s.Fill)).Children(func() {
						ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center), s.PaddingX(12), s.PaddingY(6), s.Background(theme.CodeWell), s.BorderWidth(0, 0, 1, 0), s.BorderColor(theme.BorderSoft)).Children(func() {
							theme.MonoText(f.Path, 11.5, theme.Text)
							ui.Row().Style(s.Gap(10)).Children(func() {
								theme.TextLabel("+"+itoa(int(f.Additions)), 11.5, theme.Ok)
								theme.TextLabel("-"+itoa(int(f.Deletions)), 11.5, theme.Bad)
							})
						})
						ui.Column().Style(s.Grow(1), s.Height(s.Fill)).Children(func() {
							ds := &editor.DiffState{
								Old:          editor.NewBuffer(f.OldContent),
								New:          editor.NewBuffer(f.NewContent),
								Layout:       diffLayoutOf(layout),
								ContextLines: 4,
								Theme:        theme.EditorTheme,
							}
							editor.DiffView(ds).Style(s.Width(s.Fill), s.Height(s.Fill))
							ds.Refresh()
						})
					})
				})
			})
		})
	})
}

func currentChangeFiles(st *store.Store) []model.DiffFile {
	if st.TV.ChangesSource.Get() == "mr" {
		return st.MR.Files.Get()
	}
	return st.DiffFiles.Get()
}

func currentChangeSel(st *store.Store) int {
	if st.TV.ChangesSource.Get() == "mr" {
		return st.MR.DiffSelIdx.Get()
	}
	return st.DiffSelIdx.Get()
}

func baseName(p string) string {
	for i := len(p) - 1; i >= 0; i-- {
		if p[i] == '/' {
			return p[i+1:]
		}
	}
	return p
}

func VerifyTab(st *store.Store) {
	ui.Row().Style(s.Width(s.Fill), s.Height(s.Fill)).Children(func() {
		// Left: verification history + mobile run list
		ui.Column().Style(s.Width(356), s.Height(s.Fill), s.Background(theme.BgSide), s.BorderWidth(0, 0, 0, 1), s.BorderColor(theme.Border)).Children(func() {
			ui.ScrollView().Style(s.Width(s.Fill), s.Height(s.Fill)).Children(func() {
				ui.Column().Style(s.Padding(12), s.Gap(12), s.Width(s.Fill)).Children(func() {
					ui.Dynamic(func() {
						vs := st.Ledger.Get().Verifications
						ui.Column().Style(s.Gap(6)).Children(func() {
							theme.SectionTitle("Core 独立验收 (" + itoa(len(vs)) + ")")
							if len(vs) == 0 {
								theme.Muted("尚未触发命令级独立验收。")
							}
							for i := 0; i < minInt(len(vs), 6); i++ {
								v := vs[i]
								ui.Column().Style(s.Gap(4), s.Padding(9), s.Background(theme.Card), s.BorderWidth(1), s.BorderColor(theme.BorderSoft), s.Radius(6)).Children(func() {
									ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center)).Children(func() {
										theme.StatusBadge(v.Status)
										theme.Dim("第 " + itoa(int(v.Attempt)) + " 轮")
									})
									theme.TextLabel(trunc(v.Verification.Summary, 48), 11.5, theme.TextSub)
								})
							}
						})
					})

					theme.Divider()

					ui.Dynamic(func() {
						runs := st.Mobile.Runs.Get()
						theme.SectionTitle("移动验证运行 (" + itoa(len(runs)) + ")")
						if len(runs) == 0 {
							theme.Muted("发起任务时开启「移动端闭环验证」后，每次构建装机与 UI 断言都会记录在这里。")
						}
						for i := 0; i < minInt(len(runs), 8); i++ {
							r := runs[i]
							idx := i
							sel := idx == st.Mobile.SelRunIdx.Get()
							bg := theme.Card
							bd := theme.BorderSoft
							if sel {
								bg = s.Hex("#18253A")
								bd = s.Hex("#2B4A7D")
							}
							ui.Button("").Label(trunc(r.DeviceID, 28)).OnClick(func() { st.SelectMobileRunFrom(runs, idx) }).Style(
								s.Width(s.Fill), s.Background(bg), s.BorderWidth(1), s.BorderColor(bd), s.Radius(8),
								s.Padding(10), s.Align(s.Start), s.Justify(s.Start), s.Hover(s.Background(theme.HoverBg)),
							).Children(func() {
								ui.Column().Style(s.Width(s.Fill), s.Align(s.Start), s.Gap(6)).Children(func() {
									ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center), s.Width(s.Fill)).Children(func() {
										theme.CodeChip(strings.ToUpper(r.Platform))
										theme.StatusBadge(r.Status)
									})
									theme.TextLabel(trunc(r.DeviceID, 28), 11.5, theme.Text)
								})
							})
						}
					})
				})
			})
		})

		// Right: selected run steps + large native screenshot frame + zoom action
		ui.Column().Style(s.Grow(1), s.Height(s.Fill), s.Padding(14), s.Gap(10)).Children(func() {
			ui.Dynamic(func() {
				runs := st.Mobile.Runs.Get()
				idx := st.Mobile.SelRunIdx.Get()
				if idx < 0 || idx >= len(runs) {
					theme.EmptyState("phone", "还没有移动端验证证据", "任务开启移动端验证并进入验证阶段后，这里会展示每一步断言与模拟器原生截图。", "在设备页手动跑一次验证", func() { st.SetTab("pool"); st.TV.PoolSubTab.Set("devices") })
					return
				}
				r := runs[idx]
				shotPath := st.Mobile.ShotPath.Get()
				shotBM := st.Mobile.ShotBitmap.Get()
				ui.Column().Style(s.Gap(6)).Children(func() {
					ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center)).Children(func() {
						theme.SectionTitle("运行步骤 (" + itoa(len(r.Steps)) + ")")
						theme.BtnIcon("eye", "放大截图", false, func() { st.TV.ShotZoomOpen.Set(true) }).Style(s.PaddingY(3))
					})
					for i := 0; i < minInt(len(r.Steps), 5); i++ {
						sr := r.Steps[i]
						ui.Row().Style(s.Gap(8), s.Align(s.Center)).Children(func() {
							theme.StatusBadge(sr.Status)
							theme.TextLabel(trunc(sr.Action+"  "+sr.Label, 40), 11.5, theme.Text)
						})
					}
					if len(r.Screenshots) > 1 {
						ui.Row().Style(s.Gap(5)).Children(func() {
							for si, sp := range r.Screenshots {
								p := sp
								theme.Pill("图 "+itoa(si+1), shotPath == p, func() { st.SelectMobileShot(p) }).Style(s.PaddingX(7), s.PaddingY(3))
							}
						})
					}
				})

				ui.Column().Style(s.Grow(1), s.Background(theme.CodeWell), s.BorderWidth(1), s.BorderColor(theme.BorderSoft), s.Radius(10), s.Align(s.Center), s.Justify(s.Center), s.Gap(12), s.Width(s.Fill)).Children(func() {
					if shotBM != nil {
						ui.Column().Style(s.Width(268), s.Height(546), s.Background(theme.BgSide), s.BorderWidth(2), s.BorderColor(s.Hex("#2B384A")), s.Radius(24), s.Padding(6)).Children(func() {
							ui.Image(shotBM).Style(s.Width(s.Fill), s.Height(s.Fill))
						})
						theme.Dim(trunc(shotPath, 72))
					} else {
						theme.Muted("暂无截图")
					}
				})
			})
		})
	})
}
