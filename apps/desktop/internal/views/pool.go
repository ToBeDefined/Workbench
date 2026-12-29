package views

import (
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"wb/desktop/internal/store"
	"wb/desktop/internal/theme"
)

func PoolView(st *store.Store) {
	ui.Column().Style(s.Gap(14), s.Width(s.Fill)).Children(func() {
		theme.Panel(func() {
			theme.SectionTitle("导入本地目录池槽位")
			theme.Muted("适用于 FutuClient1、FutuClient2 这类由根壳仓拉取多个子仓的多目录并行开发模式。导入后选择「目录池」隔离模式的任务会独占领取空闲槽位，完成后自动回收。")
			ui.Row().Style(s.Gap(8), s.Align(s.Center)).Children(func() {
				ui.TextInput(st.PoolPath).Placeholder("输入本地工程目录绝对路径，如 /Users/you/Git/FutuClient1").Style(theme.InputBox, s.Grow(1), s.Height(34))
				theme.Btn("导入槽位", true, func() { st.ImportPool() })
			})
		})

		ui.Dynamic(func() {
			r := st.Resources.Get()
			ui.Column().Style(s.Gap(14)).Children(func() {
				theme.Panel(func() {
					ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center)).Children(func() {
						theme.SectionTitle("目录池槽位 (" + itoa(len(r.PoolSlots)) + ")")
						theme.Btn("刷新资源", false, func() { st.RefreshResources() })
					})
					if len(r.PoolSlots) == 0 {
						theme.Muted("尚未导入槽位。导入本地工程目录后，pool 模式任务会自动分配独占槽位。")
					}
					for _, sl := range r.PoolSlots {
						si := sl
						ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center), s.PaddingY(8), s.BorderWidth(0, 0, 1, 0), s.BorderColor(theme.BorderSoft)).Children(func() {
							ui.Row().Style(s.Gap(10), s.Align(s.Center)).Children(func() {
								theme.CodeChip(si.ID)
								theme.Badge(theme.StatusCN(si.State), theme.StatusTone(si.State))
								theme.MonoText(si.RootPath, 11, theme.TextSub)
							})
							if si.HolderTask != nil && *si.HolderTask != "" {
								tid := *si.HolderTask
								theme.BtnSmall("占用任务 "+shortID(tid), false, func() { st.SelectTask(tid) })
							}
						})
					}
				})

				theme.Panel(func() {
					theme.SectionTitle("移动设备租约 (" + itoa(len(r.Devices)) + ")")
					theme.Muted("任务执行移动验证时自动独占设备租约，完成后释放，避免两个任务同时往同一台模拟器安装和点击。")
					if len(r.Devices) == 0 {
						theme.Muted("当前没有活动的设备租约。查看全部模拟器与 AVD 列表请进入「设备与移动证据」。")
					}
					for _, d := range r.Devices {
						di := d
						ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center), s.PaddingY(6)).Children(func() {
							ui.Row().Style(s.Gap(8)).Children(func() {
								theme.CodeChip(di.Platform)
								theme.MonoText(di.DeviceID, 11, theme.Text)
								theme.Muted(di.Name)
							})
							theme.Badge(theme.StatusCN(di.State), theme.StatusTone(di.State))
						})
					}
					theme.BtnSmall("打开设备与移动证据", false, func() { st.SetTab("mobile") })
				})
			})
		})
	})
}
