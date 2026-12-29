package views

import (
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"wb/desktop/internal/store"
	"wb/desktop/internal/theme"
)

func MobileView(st *store.Store) {
	ui.Column().Style(s.Gap(14), s.Width(s.Fill)).Children(func() {
		theme.Panel(func() {
			ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center)).Children(func() {
				ui.Dynamic(func() {
					pf := st.Mobile.PlatformFilter.Get()
					ui.Row().Style(s.Gap(6)).Children(func() {
						theme.Pill("全部平台", pf == "all", func() { st.SetMobilePlatformFilter("all") })
						theme.Pill("iOS 模拟器", pf == "ios", func() { st.SetMobilePlatformFilter("ios") })
						theme.Pill("Android", pf == "android", func() { st.SetMobilePlatformFilter("android") })
					})
				})
				theme.Btn("刷新设备列表", false, func() { st.RefreshMobileDevices() })
			})
			theme.Muted("自动验证优先租用「未启动」的模拟器并以无头方式启动，绝不打断你正在使用的模拟器；验证完成后只关闭由本次任务自行启动的设备。")
		})

		theme.Panel(func() {
			ui.Dynamic(func() {
				devs := st.Mobile.Devices.Get()
				theme.SectionTitle("可用模拟器与设备 (" + itoa(len(devs)) + ")")
				if len(devs) == 0 {
					theme.Muted("未发现可用模拟器或 AVD。请确认 Xcode 模拟器或 Android SDK 已安装，点击上方「刷新设备列表」重试。")
				}
				ui.Column().Style(s.MaxHeight(260)).Children(func() {
					ui.ScrollView().Style(s.MaxHeight(260)).Children(func() {
						ui.Column().Style(s.Width(s.Fill)).Children(func() {
							for _, d := range devs {
								di := d
								ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center), s.PaddingY(6), s.BorderWidth(0, 0, 1, 0), s.BorderColor(theme.BorderSoft), s.Width(s.Fill)).Children(func() {
									ui.Row().Style(s.Gap(8), s.Align(s.Center)).Children(func() {
										platTag := "iOS"
										if di.Platform == "android" {
											platTag = "Android"
										}
										theme.CodeChip(platTag)
										theme.TextLabel(di.Name, 12, theme.Text)
										theme.Muted(di.Runtime)
										stCol := "muted"
										if di.State == "booted" {
											stCol = "ok"
										}
										theme.Badge(theme.StatusCN(di.State), stCol)
										theme.Badge("租约:"+theme.StatusCN(di.LeaseState), map[bool]string{true: "warn", false: "muted"}[di.LeaseState == "leased"])
									})
									ui.Row().Style(s.Gap(6)).Children(func() {
										if di.State != "booted" && di.LeaseState != "leased" {
											theme.BtnSmall("无头启动", false, func() { st.BootMobile(di.LeaseKey) })
										}
										if di.State == "booted" && di.LeaseState != "leased" {
											theme.BtnSmall("关闭", false, func() { st.ShutdownMobile(di.LeaseKey) })
										}
									})
								})
							}
						})
					})
				})
			})
		})

		ui.Row().Style(s.Gap(14), s.Align(s.Start), s.Width(s.Fill)).Children(func() {
			// Left column: run ad-hoc + recent runs
			ui.Column().Style(s.Width(420), s.Gap(12)).Children(func() {
				theme.Panel(func() {
					theme.SectionTitle("手动触发一次移动验收")
					theme.Muted("在工程目录执行自动构建安装、启动，再按你的步骤做 UI 操作与截图（用于快速试跑，或补充证据）。")
					ui.TextInput(st.Mobile.AdhocCwd).Placeholder("iOS / Android 工程目录绝对路径").Style(theme.InputBox, s.Width(s.Fill), s.Height(32))
					ui.TextInput(st.Mobile.AdhocAssertText).Placeholder("可选：必须出现在屏幕上的文本（自动截图留证）").Style(theme.InputBox, s.Width(s.Fill), s.Height(32))
					ui.TextArea(st.Mobile.AdhocStepsText).Placeholder("可选步骤，每行一条：\n点击:登录\n输入:13800000000\n断言:欢迎回来\n截图:首页").Style(theme.InputBox, s.Width(s.Fill), s.Height(88))
					ui.Dynamic(func() {
						lbl := "开始移动构建与验证"
						if st.Mobile.RunningVerify.Get() {
							lbl = "正在下发任务…"
						}
						theme.Btn(lbl, true, func() { st.RunAdhocMobileVerify() })
					})
				})

				theme.Panel(func() {
					ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center)).Children(func() {
						theme.SectionTitle("最近移动验证运行")
						theme.BtnSmall("刷新记录", false, func() { st.LoadRecentMobileRuns() })
					})
					ui.Dynamic(func() {
						runs := st.Mobile.AllRecentRuns.Get()
						if len(runs) == 0 {
							theme.Muted("还没有移动验证运行记录。任务开启移动验证后或点击左侧手动触发后在此汇总。")
						}
						for i := 0; i < minInt(len(runs), 12); i++ {
							r := runs[i]
							idx := i
							sel := idx == st.Mobile.SelRunIdx.Get()
							theme.ListRow(sel, func() { st.SelectRecentMobileRunFrom(runs, idx) }, func() {
								ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center)).Children(func() {
									ui.Row().Style(s.Gap(6)).Children(func() {
										theme.CodeChip(r.Platform)
										theme.StatusBadge(r.Status)
									})
									theme.Dim(itoa(len(r.Screenshots)) + " 张截图")
								})
								theme.TextLabel(trunc(r.Summary, 54), 11, theme.TextSub)
							})
						}
					})
				})
			})

			// Right column: selected run evidence + screenshot
			ui.Column().Style(s.Grow(1), s.Gap(12)).Children(func() {
				theme.Panel(func() {
					theme.SectionTitle("步骤明细与截图证据")
					ui.Dynamic(func() {
						runs := st.Mobile.AllRecentRuns.Get()
						idx := st.Mobile.SelRunIdx.Get()
						if idx < 0 || idx >= len(runs) {
							theme.Muted("从左侧选择一次验证运行，查看每一步的通过/失败原因和模拟器原生截图。")
							return
						}
						r := runs[idx]
						theme.TextLabel(r.Summary, 12, theme.Text)
						theme.CodeChip("设备 " + trunc(r.DeviceID, 26))
						theme.CodeChip("耗时 " + itoa(int(r.DurationMS)) + " ms")
						ui.Column().Style(s.MaxHeight(200)).Children(func() {
							for _, sr := range r.Steps {
								si := sr
								ui.Row().Style(s.Gap(8), s.Align(s.Center), s.PaddingY(3)).Children(func() {
									theme.StatusBadge(si.Status)
									theme.TextLabel(trunc(si.Action+"  "+si.Label, 30), 11, theme.Text)
								})
							}
						})
						if len(r.Screenshots) > 0 {
							ui.Row().Style(s.Gap(6)).Children(func() {
								for i, sp := range r.Screenshots {
									p := sp
									theme.BtnSmall("截图 "+itoa(i+1), st.Mobile.ShotPath.Get() == p, func() { st.SelectMobileShot(p) })
								}
							})
						}
					})
				})

				theme.Panel(func() {
					ui.Dynamic(func() {
						theme.Dim(st.Mobile.ShotCaption.Get())
					})
					ui.Column().Style(s.Height(520), s.Background(theme.CodeWell), s.BorderWidth(1), s.BorderColor(theme.Border), s.Radius(6), s.Align(s.Center), s.Justify(s.Center), s.Width(s.Fill)).Children(func() {
						if bm := st.Mobile.ShotBitmap.Get(); bm != nil {
							ui.Image(bm).Style(s.Width(440), s.Height(440), s.MaxWidth(s.Fill), s.MaxHeight(450))
						} else {
							theme.Muted("模拟器截图将以原生位图显示在这里（非 WebView）。")
						}
					})
				})
			})
		})
	})
}
