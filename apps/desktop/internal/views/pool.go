package views

import (
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"wb/desktop/internal/components"
	"wb/desktop/internal/store"
	"wb/desktop/internal/theme"
)

// ResourcesView is the sidebar-footer utility for directory pool and simulator resources.
func ResourcesView(st *store.Store) {
	ui.Column().Style(s.Gap(14), s.Width(s.Fill)).Children(func() {
		ui.Row().Style(s.Gap(6)).Children(func() {
			components.SlidingPills("资源与设备分段", st.TV.PoolSubTab, []string{"pool", "devices"}, []string{"目录池槽位", "模拟器与移动验证"}).Style(s.AlignSelf(s.Start))
		})
		ui.Watch(st.TV.PoolSubTab.Get, func(v string, _ string) {
			if v == "devices" {
				st.RefreshMobileDevices()
			}
		})
		ui.Dynamic(func() {
			if st.TV.PoolSubTab.Get() == "devices" {
				renderMobileResourcePanel(st)
			} else {
				renderPoolSlotsPanel(st)
			}
		})
	})
}

func renderPoolSlotsPanel(st *store.Store) {
	ui.Column().Style(s.Gap(14)).Children(func() {
		theme.Panel(func() {
			theme.SectionTitle("导入目录池槽位（如 FutuClient1..N）")
			ui.Row().Style(s.Gap(8), s.Align(s.Center)).Children(func() {
				ui.TextInput(st.PoolPath).Placeholder("本地工程目录绝对路径，如 /Users/you/Git/FutuClient1").Style(theme.InputBox, s.Grow(1), s.Height(34))
				theme.BtnIcon("plus", "导入槽位", true, func() { st.ImportPool() })
			})
		})
		ui.Dynamic(func() {
			r := st.Resources.Get()
			theme.Panel(func() {
				ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center)).Children(func() {
					theme.SectionTitle("目录池槽位 (" + itoa(len(r.PoolSlots)) + ")")
					theme.BtnIcon("refresh", "刷新", false, func() { st.RefreshResources() }).Style(s.PaddingY(3))
				})
				if len(r.PoolSlots) == 0 {
					theme.Muted("尚未导入槽位。导入后选择「目录池」隔离的任务会独占分配。")
				}
				for _, sl := range r.PoolSlots {
					si := sl
					ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center), s.PaddingY(8), s.BorderWidth(0, 0, 1, 0), s.BorderColor(theme.BorderSoft)).Children(func() {
						ui.Row().Style(s.Gap(8), s.Align(s.Center)).Children(func() {
							theme.CodeChip(si.ID)
							theme.Badge(theme.StatusCN(si.State), theme.StatusTone(si.State))
							theme.MonoText(si.RootPath, 11, theme.TextSub)
						})
						if si.HolderTask != nil && *si.HolderTask != "" {
							tid := *si.HolderTask
							theme.BtnSmall("占用任务", false, func() { st.SelectTask(tid) })
						}
					})
				}
			})
		})
	})
}

func renderMobileResourcePanel(st *store.Store) {
	ui.Column().Style(s.Gap(14)).Children(func() {
		theme.Panel(func() {
			ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center)).Children(func() {
				ui.Dynamic(func() {
					pf := st.Mobile.PlatformFilter.Get()
					ui.Row().Style(s.Gap(5)).Children(func() {
						theme.Pill("全部", pf == "all", func() { st.SetMobilePlatformFilter("all") })
						theme.Pill("iOS", pf == "ios", func() { st.SetMobilePlatformFilter("ios") })
						theme.Pill("Android", pf == "android", func() { st.SetMobilePlatformFilter("android") })
					})
				})
				theme.BtnIcon("refresh", "刷新设备", false, func() { st.RefreshMobileDevices() }).Style(s.PaddingY(4))
			})
			ui.Dynamic(func() {
				devs := st.Mobile.Devices.Get()
				theme.Muted("模拟器/AVD 列表 (" + itoa(len(devs)) + ")")
				for _, d := range devs {
					di := d
					ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center), s.PaddingY(6), s.BorderWidth(0, 0, 1, 0), s.BorderColor(theme.BorderSoft)).Children(func() {
						ui.Row().Style(s.Gap(8), s.Align(s.Center)).Children(func() {
							theme.CodeChip(di.Platform)
							theme.TextLabel(di.Name, 12, theme.Text)
							theme.Dim(di.Runtime)
							theme.Badge(theme.StatusCN(di.State), map[bool]string{true: "ok", false: "muted"}[di.State == "booted"])
							if di.LeaseState == "leased" {
								theme.Badge("占用中", "warn")
							}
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

		theme.Panel(func() {
			theme.SectionTitle("手动触发移动构建与验收")
			ui.Column().Style(s.Gap(8)).Children(func() {
				ui.TextInput(st.Mobile.AdhocCwd).Placeholder("工程目录绝对路径").Style(theme.InputBox, s.Width(s.Fill), s.Height(32))
				ui.TextInput(st.Mobile.AdhocAssertText).Placeholder("可选：屏幕上必须出现的文本（自动截图）").Style(theme.InputBox, s.Width(s.Fill), s.Height(32))
				ui.TextArea(st.Mobile.AdhocStepsText).Placeholder("可选步骤（每行一条）：\n点击:登录\n输入:13800000000\n断言:欢迎回来\n截图:首页").Style(theme.InputBox, s.Width(s.Fill), s.Height(76))
				theme.BtnIcon("phone", "开始移动验证", true, func() { st.RunAdhocMobileVerify() })
			})
		})
	})
}
